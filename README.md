# Remote Workspace

[![CI](https://github.com/ngominhtrungcmag/remote-workspace/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ngominhtrungcmag/remote-workspace/actions/workflows/ci.yml)
[Download preview](#download-the-preview) · [Releases](https://github.com/ngominhtrungcmag/remote-workspace/releases) · [Documentation](docs/README.md) · [Contributing](CONTRIBUTING.md)

A native, local-first workspace for SSH, SFTP, and remote desktops, built with Rust and GPUI. macOS is the primary platform, with portable previews for Linux and Windows x64.

![Remote Workspace host inventory with SSH and RDP profiles, favorites, and environment filters](evidence/host-inventory.png)

*Current Rust/GPUI build on macOS, using example host profiles.*

## What you can do

- **Organize hosts.** Store SSH and RDP profiles locally in SQLite. Filter by favorite, tag, protocol, or Development, Staging, and Production. Preview `~/.ssh/config` imports, including supported `ProxyJump` and `IdentityFile` entries, and import or export JSON metadata.
- **Work across terminal tabs.** Open multiple local and SSH sessions, search scrollback, and use Quick Connect or reviewed snippets from the `⌘K` command palette. Session history restores disconnected entries; reconnecting is explicit.
- **Browse and transfer files.** Use the dual-pane SFTP browser to upload or download individual files, create folders, rename, and delete. Cancel an active transfer, see download progress, and review collisions before replacing files.
- **Use network tools.** Set up loopback-only SSH port forwarding, review ProxyJump routes, run connection diagnostics, and open macOS `/dev/cu.*` serial devices.
- **Remote desktops (macOS, local development build).** Choose a saved PC or Quick Connect to open a native Remote Workspace session. The bundled FreeRDP helper requires TLS and NLA. Compare the SHA-256 fingerprint with a trusted copy before signing in. Signing in pins it locally per endpoint; changes block sign-in. Optionally save one account per PC and certificate in macOS Keychain after successful sign-in. The published 1.2.0 downloads still use an external client.
- **Keep data local.** Unknown SSH host keys require approval before authentication; changed keys block it. SSH supports an agent, a selected key, or one-shot password delivery. macOS Keychain stores saved secrets; inventory exports exclude credentials and trust decisions. The app offers English and Vietnamese, light and dark themes, and optional on-device assistance when the signed helper and Apple Intelligence are available.

## Download the preview

For the [v1.2.0 Rust/GPUI preview](https://github.com/ngominhtrungcmag/remote-workspace/releases/tag/v1.2.0), choose the archive for your platform and extract it. The older [v1.0.1](https://github.com/ngominhtrungcmag/remote-workspace/releases/tag/v1.0.1) is from the earlier macOS implementation.

| Platform | Download | Run after extracting |
|---|---|---|
| macOS 14+, Apple Silicon | [ZIP](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.2.0/Remote-Workspace-1.2.0-macos-arm64.zip) | Open `Remote Workspace.app` |
| macOS 14+, Intel | [ZIP](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.2.0/Remote-Workspace-1.2.0-macos-x86_64.zip) | Open `Remote Workspace.app` |
| Linux x86_64 (Ubuntu 24.04) | [TAR.GZ](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.2.0/Remote-Workspace-1.2.0-linux-x86_64.tar.gz) | Run `./remote-workspace` from the extracted directory |
| Windows x64 | [ZIP](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.2.0/Remote-Workspace-1.2.0-windows-x86_64.zip) | Open `Remote-Workspace.exe` from the extracted directory |

Compare your archive's SHA-256 hash with its entry in [SHA256SUMS.txt](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.2.0/SHA256SUMS.txt). Run `shasum -a 256 <archive>` on macOS, `sha256sum <archive>` on Linux, or `Get-FileHash -Algorithm SHA256 <archive>` in PowerShell, replacing `<archive>` with the downloaded filename.

Linux and Windows builds are portable previews. Leave `rdp-helper` (or `rdp-helper.exe`) next to the app. Linux needs an X11 or Wayland desktop, a Vulkan driver, and the runtime libraries for FreeType, XCB, and XKB (on Ubuntu: `libfreetype6 libxcb1 libxkbcommon0 libxkbcommon-x11-0 libvulkan1`; Mesa drivers are available as `mesa-vulkan-drivers`). Install `openssh-client` to use SSH and SFTP on Linux.

macOS previews are ad-hoc signed, with no Apple Developer ID certificate or Apple notarization. Gatekeeper may block them on first launch. Updates are manual.

## Build from source

To build the macOS bundle, install stable Rust, Python 3.11+, CMake 3.31 (or `uv`) and the macOS Xcode command-line tools. The first build downloads checksum-pinned FreeRDP and OpenSSL source archives and builds static libraries. Then run:

```sh
git clone https://github.com/ngominhtrungcmag/remote-workspace.git
cd remote-workspace
python3 scripts/check-quality.py
./bundle-app.sh
open '.build/NativeApp/Remote Workspace.app'
```

`./bundle-app.sh --install` copies the bundle to `/Applications/Remote Workspace.app` and backs up an existing installation. The Cargo workspace is the build and test entry point; the [architecture guardrails](docs/implementation/ARCHITECTURE-LINT.md) add executable dependency and FFI policy checks before Clippy and tests; a macOS 26 SDK on Apple Silicon enables the optional Foundation Models helper build.

## Offline replay

![Offline replay showing the first of four locally decoded RDP test frames](evidence/offline-replay.png)

*Offline replay tests local decoding. Live RDP runs separately in a per-session helper on macOS.*

## Current limits

- In this source build, use **More → Quick details** to inspect a saved host offline. In the terminal strip, **Pin** keeps the selected tab at the front with other pinned tabs. The arrows reorder tabs within each group. Pins reset on quit.
- Use **Rename** to give a terminal tab a temporary name. Save a blank name to reset it. The original host and production indicator stay visible.
- With a running terminal focused, press **⌘D** (**Ctrl+Shift+D** on Linux and Windows) or use the duplicate button. A local tab starts a fresh shell. An SSH tab opens a new sign-in form for review with the original account and route. It does not copy passwords, commands or output, or change your saved quick sign-in. Finish pending SSH setup or paste review first. Serial tabs cannot be duplicated.
- With two or more terminal tabs open, choose **Side by side** or **Stack** to pair the current tab with the next one (the last pairs with the first). Drag the divider to resize or double-click it for equal panes. Changing orientation keeps the divider ratio. **Unsplit** keeps both tabs open. Only one pair is retained per run. History contains metadata only; terminal output and credentials are not persisted there.
- With the terminal focused, press **⌘J** to switch between paired panes, even when maximized, and **⌘Enter** to maximize or restore. On Linux and Windows use **Ctrl+Shift+J** and **Ctrl+Shift+Enter**. Finish composing text or resolve a multiline paste prompt first.
- SFTP uses system OpenSSH in batch mode. It supports single-file transfers, with no folder upload, Finder drag-and-drop, or external editor sync. Uploads show activity and file size rather than a percentage. Filenames containing OpenSSH batch metacharacters (`*`, `?`, `[`, `]`, `\`) cannot be operated on; server filenames with newlines may produce misleading listings.
- ProxyJump hops authenticate through the SSH agent. Load passphrase-protected keys into the agent for SFTP or tunnels. SSH config import does not apply `Include`, `Match`, or `Host *` rules and blocks hosts using `ProxyCommand`.
- Linux and Windows do not have the macOS Keychain integration. Live RDP and serial connections are macOS-only. Windows x64 has no SSH, SFTP, or tunnel backend yet.
- Built-in RDP is experimental. Select 1280×800, 1600×900, 1920×1080 or 2560×1440 at sign-in. This Mac remembers the requested size per endpoint after connection. **Fit resolution** and **Retina** use Display Control when available, capped at 2560×1600. **More** can request two adjacent virtual monitors in one combined view. View only suspends input forwarding and resizing.
- Right-click a saved PC in either layout to connect, edit or change its favorite status. For a previously verified PC, **Connect with saved account** signs in with the account saved for that certificate in Keychain. Manual sign-in remains available.
- Choose **Settings** from the PC’s context menu or details panel to configure it offline. **General** sets RD Gateway, **Display** selects the last used mode, Fit, Retina or a fixed size and quality options, and **Devices** controls audio playback. **Save** writes only to this Mac. **Save & Connect** starts a connection; **Save & Return** brings an existing session forward without interrupting it. In a live desktop, use **Session options → PC settings** to edit defaults for next time. Profiles with the same address and port share settings. Changing either selects a different set of defaults; check the gateway before connecting.
- Before entering your password, open **Session options** to change clipboard, audio, display quality or PDF printing. **Apply and reconnect** applies those changes together and clears any typed password. Esc discards pending channel edits. **PC settings** can save the gateway, audio playback, H.264 and adaptive quality per endpoint.
- With Clipboard enabled, use **More** to transfer Unicode text (64 KiB) or images (up to 2,097,152 pixels) explicitly. **Auto text** shares new text both ways while the writable remote desktop has focus, including sensitive text. Images always require a manual action. Command+C/X/V stay within Windows.
- Microphone access requires per-session confirmation and macOS permission. Switching tabs or opening Quick Connect ends a microphone session. Detach and automatic reconnect are unavailable while sharing the microphone. **PDF printer** requests a virtual printer using Microsoft Print to PDF; review each job locally before printing (one pending PDF, 8 MiB maximum, 100 pages).
- Drop up to 16 regular files from Finder and confirm to reconnect with a read-only copy in `\\tsclient\Share` (64 MiB total). Copy the files from there in Windows Explorer. No other files in their folders are included.
- Use Command +/−/0 or Command-scroll for local zoom up to 4×. Pan with drag or arrow keys in Pan mode. With two virtual displays at 2560×800, a second Mac display can show the right half read-only.
- Scroll horizontally or vertically over the remote desktop. Command+Left/Right goes to the start/end of a line; Command+Up/Down goes to the start/end of a document. Hold Shift to select. Command+[ and Command+] send Back and Forward. Command+B/I/U/O/N/P/R/L send the corresponding Windows Ctrl shortcuts.
- Closing a live tab, closing its window or choosing **Disconnect** asks for confirmation. **Disconnect** leaves the tab open. Choose **Reconnect** or press Enter with the disconnected desktop focused to start a fresh handshake.
- In fullscreen, hover at the top center or press Shift+Esc to reach the floating controls. Pin them to keep them visible. The controls stay visible when microphone sharing is requested or a print job needs review.
- Command+Shift+I pins a tab. Drag within a pin group to reorder. Command+Shift+D moves a live tab to another window and turns off automatic clipboard sync. In the PC library, use `folder:Name` in Tags to group PCs. Import a supported `.rdp` file for manual review or export an endpoint without credentials. Unsupported directives are rejected.
- Folder sharing makes a temporary, read-only copy of the chosen folder (64 MiB, 1024 entries, depth 12). Dot-prefixed entries are skipped and links are rejected. The remote PC can read and retain copies of shared data. Use a dedicated folder containing only files you intend to share.
- **Auto reconnect** keeps credentials in session memory for up to three retries after a transport failure (2, 5 and 10 seconds). Direct sessions only, without a shared folder. Authentication or certificate failures stop retries. **RD Gateway** uses separate HTTPS gateway credentials and certificate verification before the target PC. Kerberos is disabled. Windows interoperability, performance and distribution checks remain open.
- Sort saved PCs by name, favorites or address. In the RDP window, Command+T opens Quick Connect and the session switcher. An already open direct connection is selected again. Command+Shift+T reopens a recently closed direct address with a fresh handshake. Up to eight such addresses are kept in memory until the window closes.
- Click **Connected** to view the route, certificate fingerprint, resolution, duration, received frames per second and requested channels. Frame counts measure updates received by the app; a static desktop can show zero.
- Use Command+1 through Command+9 or Command+Shift+[ and ] to switch tabs, Command+W to close, Command+Shift+H to hide or show the tab strip, and Command+Shift+P for in-memory previews. Other tabs remain connected and retain their latest frame in memory. Fit resolution and Retina choices are remembered locally per PC. The Keyboard menu includes F1–F12, snapping, Task Manager and other Windows shortcuts.
- After `./build-native.sh` on macOS, run `sh crates/rdp-helper/tests/run-loopback.sh` to verify certificate rejection, geometry negotiation, NLA, frames and input against a disposable local peer.

### Manual RDP validation (local experimental macOS build)

Use an authorized disposable test server and a fingerprint obtained through a trusted channel; do not use production servers. This checklist is a validation plan, not a claim of completed testing (US-021, US-030, FR-021, SEC-T06).

- [ ] On first connection, compare the displayed certificate fingerprint with the trusted copy before signing in; reject an unverified certificate.
- [ ] Change the test server certificate and reconnect to the same endpoint; confirm the mismatch blocks sign-in.
- [ ] Connect with a fixed size, resize the window, and check that the remote resolution stays fixed while the picture scales. If the server supports Display Control, enable **Fit resolution**, resize again, and check that the remote resolution follows.
- [ ] With a server that does not support Display Control, check that the session remains usable at fixed resolution and scales locally rather than depending on remote resizing.
- [ ] Enter and exit full screen; check the picture and input. Enable view-only and verify keyboard and mouse input are not forwarded; disable it and verify input resumes.
- [ ] Exercise the **Keyboard** menu and confirm its shortcuts reach the remote desktop.
- [ ] Disconnect and confirm the session closes; reconnect only explicitly.

#### Planned capabilities — conditional validation

Run these checks only if the relevant capability becomes available; they do not imply it is shipped or has passed testing.

- [ ] **Clipboard:** Confirm sharing is optional and text is transferred only by explicit user action; verify disabled sharing transfers nothing and non-text content is not transferred.
- [ ] **Keychain:** Opt in to saving a test credential, reconnect using it, then remove it and verify it is no longer available; confirm secrets do not appear in logs or exports.
- [ ] **Reconnect:** Interrupt a direct session with auto reconnect on and off. Check cancellation, retry limits, changed-certificate blocking and no automatic retry after manual disconnect.
- [ ] **HiDPI:** Test standard and Retina displays, including moving the window between them; check scaling, sharpness, and input alignment.
- [ ] **Sound:** Check remote audio when enabled, silence when disabled, and cleanup after disconnect.
- [ ] **Read-only folder snapshot:** Share a disposable snapshot explicitly; verify expected files are readable, remote writes cannot alter local files, and access ends on disconnect.
- [ ] **Tabs and thumbnail:** Open multiple sessions, switch tabs, and check thumbnail updates and session isolation; close one and verify the others remain usable.
- [ ] **Two-monitor layout:** Exercise an authorized two-monitor session, including different display arrangements; check layout, scaling, and input on both monitors.
- [ ] **H.264:** With a compatible test server, check H.264 negotiation and playback; test the unsupported case for a usable fallback or clear error.
- [ ] **Gateway:** Connect through an authorized test gateway; verify gateway and destination authentication and trust failures block access without exposing credentials.
- [ ] **Clipboard:** Enable automatic text sharing and verify that pre-existing text and background tabs stay private. Test explicit image transfer both ways. Disable sharing and verify neither transfers. Reject oversized or malformed content and confirm clipboard data is absent from logs.
- [ ] **File drop:** Drop a disposable file in each supported direction; verify contents and cancellation. Check collisions require confirmation and traversal paths, links and unauthorized drops cannot overwrite files or escape the chosen destination.
- [ ] **Saved preferences and gateway:** Save non-secret display and gateway preferences, restart, and verify they restore for the intended PC only. Confirm gateway secrets are not exported or logged and invalid or changed certificates block connection.
- [ ] **Zoom and fullscreen bar:** Change zoom and verify picture and pointer alignment; enter fullscreen, reveal and use the floating bar, then exit and verify controls and input remain usable.
- [ ] **Tab management:** Detach, pin and reorder sessions, then switch and close tabs; verify connections remain isolated and closing one does not disrupt others.
- [ ] **Grouping:** Create and change groups for disposable PCs, restart if persistence is offered, and verify membership and filtering without changing unrelated profiles.
- [ ] **.rdp import/export:** Preview and round-trip a disposable profile; reject malformed or unsafe settings without executing commands or silently overwriting profiles. Verify exports omit passwords, secrets and trust decisions.
- [ ] **Microphone:** With a disposable server, explicitly enable microphone redirection and verify audio reaches only that session; deny permission or disable it and verify no audio is forwarded, including after disconnect.
- [ ] **Physical monitors:** With multiple physical displays and a supporting server, select monitors and check layout, scaling and input on each; disconnect a display and verify a usable recovery or clear error.
- [ ] **Printer:** Explicitly redirect a test printer and print a harmless page; disable sharing and verify it is unavailable remotely and access ends on disconnect.
- [ ] **RemoteApp:** Launch an authorized test application and check window, input and closure behavior; reject an invalid or unauthorized application without launching other commands.
- [ ] **Network-adaptive quality:** Vary bandwidth and latency on a disposable connection; check quality adapts and recovers without losing input or bypassing certificate and authentication checks.

## CI and releases

GitHub Actions checks Linux (including replay from the extracted archive on X11 and Wayland), Windows x64, and both macOS architectures. macOS CI also runs the disposable loopback SSH/SFTP fixture and verifies app bundles. A version tag on `main` runs the same checks before publishing all four platform archives and `SHA256SUMS.txt` as a public pre-release. See the [release runbook](docs/11-build-release-runbook.md#native-release-artifacts) for details.

Report bugs in [GitHub Issues](https://github.com/ngominhtrungcmag/remote-workspace/issues) and vulnerabilities privately via [SECURITY.md](SECURITY.md). Licensed under the [MIT License](LICENSE).
